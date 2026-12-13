import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import ToolCallWithResponse from './ToolCallWithResponse';
import ProgressiveMessageList from './ProgressiveMessageList';
import { SessionMessages } from './sessions/SessionViewComponents';
import { ChatState } from '../types/chatState';
import type { Message } from '../api';
import type { ToolRequestMessageContent } from '../types/message';
import { SETTINGS_ROW_COPY } from './settings/toolRow/SettingsToolRowActions';

/**
 * Agent settings S5: a `settings__change` row draws Undo and Open in Settings from the
 * person-only item the settings host adds to its result, only in a live chat, and never draws
 * that item's JSON as output.
 */

const CHANGE = 'c0123456789abcdef0123456789abcdef';

const ROW_ITEM = {
  type: 'text',
  text: JSON.stringify({
    settings_row: {
      changes: [
        {
          changeId: CHANGE,
          id: 'terminal.theme',
          label: 'Terminal theme',
          before: 'ansi',
          after: 'dark',
          section: 'app',
        },
      ],
      sections: [{ label: 'App', section: 'app' }],
    },
  }),
  annotations: { audience: ['user'] },
};

const RESULT_CONTENT = [
  { type: 'text', text: `Changed: Terminal theme, from ansi to dark. Change ${CHANGE}.` },
  ROW_ITEM,
];

const ARGUMENTS = { action: 'set', params: { changes: [{ id: 'terminal.theme', value: 'dark' }] } };

const request = (name: string): ToolRequestMessageContent => ({
  type: 'toolRequest',
  id: 'tool-settings',
  toolCall: { status: 'success', value: { name, arguments: ARGUMENTS } },
});

function renderRow(name: string, { liveChat = true }: { liveChat?: boolean } = {}) {
  return render(
    <MemoryRouter>
      <ToolCallWithResponse
        sessionId="chat_7"
        liveChat={liveChat}
        isCancelledMessage={false}
        toolRequest={request(name)}
        toolResponse={{
          type: 'toolResponse',
          id: 'tool-settings',
          toolResult: { status: 'success', value: { content: RESULT_CONTENT } },
        }}
        onOpenArtifact={vi.fn()}
      />
    </MemoryRouter>
  );
}

const undoButton = () =>
  screen.queryByRole('button', { name: SETTINGS_ROW_COPY.undoName('Terminal theme') });
const openButton = () => screen.queryByRole('button', { name: SETTINGS_ROW_COPY.open });

describe('a settings__change row', () => {
  it('offers Undo and Open in Settings in a live chat', () => {
    renderRow('settings__change');
    expect(undoButton()).toBeTruthy();
    expect(openButton()).toBeTruthy();
  });

  it('offers neither outside a live chat, even with the chat’s real session id', () => {
    renderRow('settings__change', { liveChat: false });
    expect(undoButton()).toBeNull();
    expect(openButton()).toBeNull();
  });

  it('never draws the item as output', async () => {
    const { container } = renderRow('settings__change');
    await userEvent.setup().click(screen.getAllByRole('button', { expanded: false })[0]);
    // The row is open: the result's text shows, and the item beside it does not.
    expect(container.textContent).toContain('Changed: Terminal theme');
    expect(container.textContent).not.toContain('settings_row');
  });

  it('draws nothing from the item in another tool’s result', () => {
    renderRow('developer__shell');
    expect(screen.queryByRole('button', { name: SETTINGS_ROW_COPY.open })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Undo/ })).toBeNull();
  });

  it('offers only Open in Settings on a settings__read row (L4)', () => {
    renderRow('settings__read');
    expect(openButton()).toBeTruthy();
    expect(undoButton()).toBeNull();
  });
});

/**
 * The same row on each transcript surface, mounted with the props that surface really passes.
 * History is the case that matters: it hands the list the chat's REAL session id (for scrolling
 * and Branch), so a row that keyed its buttons on the session id drew Undo on every old change.
 */
const TRANSCRIPT: Message[] = [
  {
    id: 'assistant-settings',
    role: 'assistant',
    created: 1_700_000_000,
    metadata: { userVisible: true, agentVisible: true },
    content: [request('settings__change')],
  } as Message,
  {
    id: 'user-settings',
    role: 'user',
    created: 1_700_000_001,
    metadata: { userVisible: true, agentVisible: true },
    content: [
      {
        type: 'toolResponse',
        id: 'tool-settings',
        toolResult: { status: 'success', value: { content: RESULT_CONTENT } },
      },
    ],
  } as Message,
];

const isUserMessage = (message: Message) => message.role !== 'assistant';

/** The row itself is drawn, so a missing button is not a missing row. */
const expectTheRow = () =>
  expect(screen.getAllByRole('button', { expanded: false }).length).toBeGreaterThan(0);

describe('a settings__change row on each transcript surface', () => {
  it('offers Undo and Open in Settings in the live chat (BaseChat’s props)', () => {
    render(
      <MemoryRouter>
        <ProgressiveMessageList
          messages={TRANSCRIPT}
          chat={{ sessionId: 'chat_7' }}
          toolCallNotifications={new Map()}
          isUserMessage={isUserMessage}
          isStreamingMessage={false}
          chatState={ChatState.Idle}
          onOpenArtifact={vi.fn()}
          onRunInTerminal={() => true}
        />
      </MemoryRouter>
    );
    expect(undoButton()).toBeTruthy();
    expect(openButton()).toBeTruthy();
  });

  it('offers neither in History, which passes the chat’s real session id', () => {
    // SessionHistoryView's props: the real session id, no terminal, no live turn state.
    render(
      <MemoryRouter>
        <ProgressiveMessageList
          messages={TRANSCRIPT}
          chat={{ sessionId: 'chat_7' }}
          toolCallNotifications={new Map()}
          isUserMessage={isUserMessage}
          onOpenArtifact={vi.fn()}
          onRunInTerminal={null}
          batchSize={15}
          batchDelay={30}
          showLoadingThreshold={30}
        />
      </MemoryRouter>
    );
    expectTheRow();
    expect(undoButton()).toBeNull();
    expect(openButton()).toBeNull();
  });

  it('offers neither in a shared transcript', () => {
    // SharedSessionView's props: a `shared:` id, which is truthy.
    render(
      <MemoryRouter>
        <SessionMessages
          messages={TRANSCRIPT}
          sessionId="shared:token-7"
          isLoading={false}
          error={null}
          onRetry={vi.fn()}
          onOpenArtifact={vi.fn()}
        />
      </MemoryRouter>
    );
    expectTheRow();
    expect(undoButton()).toBeNull();
    expect(openButton()).toBeNull();
  });
});
