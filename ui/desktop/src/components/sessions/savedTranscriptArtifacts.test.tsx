/**
 * A saved chat and a shared one show a figure as the live chat does (artifacts.md 3): drawn in the
 * answer where it was made, by the same frame the side panel uses, and opened in the panel only when
 * the reader asks.
 *
 * The two read-only surfaces once had a renderer of their own (an inline `@mcp-ui/client` frame
 * served through `/mcp-ui-proxy`), with a second CSP, action channel and resize behaviour that
 * nothing kept in step. These specs hold both to the one renderer, with nothing to ask or repair.
 */
import React from 'react';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import SessionHistoryView from './SessionHistoryView';
import SharedSessionView from './SharedSessionView';
import { ThemeProvider } from '../../contexts/ThemeContext';
import { useArtifactChat, type ArtifactChatContextValue } from '../artifacts/ArtifactChatContext';
import { PREVIEW_COPY } from '../artifacts/copy';
import { panelStore } from '../artifacts/panel/panelStore';
import type { PanelKey } from '../artifacts/panel/panelTypes';
import { ARTIFACT_PANEL_ATTR } from '../../utils/tabCycle';
import type { Message, Session } from '../../api';
import type { SharedSessionDetails } from '../../sharedSessions';

// The mock exists to give the *absence* of an inline frame something to be an
// assertion about. A bare `UIResourceRenderer` emits nothing identifiable, so
// "no iframe rendered" would pass whether or not the inline path came back.
//
// `isUIResource` is re-exported from the REAL module via `importOriginal`
// rather than hand-rolled: ToolCallWithResponse draws a tool result only when
// that predicate says yes, so a hand-rolled stand-in that happened to be more
// permissive than the shipped one would make this whole file assert against a
// figure the app never actually draws.
vi.mock('@mcp-ui/client', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@mcp-ui/client')>();
  return {
    ...actual,
    UIResourceRenderer: vi.fn(() =>
      React.createElement('iframe', {
        'data-testid': 'mcp-ui-frame',
        title: 'mock mcp ui frame',
      })
    ),
  };
});

const listSpy = vi.hoisted(() => vi.fn<(chat: { sessionId: string }) => void>());
const artifactChat = vi.hoisted(() => ({ current: null as ArtifactChatContextValue | null }));

// A transparent spy, NOT a replacement. SessionHistoryView used to hand the
// transcript the literal string 'session-preview' — nobody's session — so every
// consumer that scopes work by id addressed a chat that does not exist. Reading
// the prop is the direct way to pin the real id; the real component still
// renders underneath, because "the panel mounts through the real chain" is the
// other half of what this file tests.
vi.mock('../ProgressiveMessageList', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../ProgressiveMessageList')>();
  const Real = actual.default;
  return {
    ...actual,
    default: (props: React.ComponentProps<typeof Real>) => {
      listSpy(props.chat as { sessionId: string });
      return React.createElement(Real, props);
    },
  };
});

// What a tool's card reads from its transcript, on both surfaces.
vi.mock('../ToolCallWithResponse', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../ToolCallWithResponse')>();
  const Real = actual.default;
  return {
    ...actual,
    default: function ToolCall(props: React.ComponentProps<typeof Real>) {
      artifactChat.current = useArtifactChat();
      return React.createElement(Real, props);
    },
  };
});

vi.mock('../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-key' }),
}));

const FIGURE_HTML = '<!doctype html><html><body><h1>Volcano</h1></body></html>';

// A figure of an old chat: this exact shape is what `isUIResource` recognises and
// what `artifactSourceFromResource` turns into a `kind: 'html'` source titled
// "Chart Visualization".
const FIGURE_RESOURCE = {
  uri: 'ui://chart/visualization',
  mimeType: 'text/html',
  blob: btoa(FIGURE_HTML),
};

const assistantWithFigureCall = {
  id: 'assistant-1',
  role: 'assistant',
  created: 1_700_000_000,
  metadata: { userVisible: true, agentVisible: true },
  content: [
    {
      type: 'toolRequest',
      id: 'tool-1',
      toolCall: {
        status: 'success',
        value: { name: 'autovisualiser__show_chart', arguments: {} },
      },
    },
  ],
} as unknown as Message;

const figureToolResponse = {
  id: 'user-1',
  role: 'user',
  created: 1_700_000_001,
  metadata: { userVisible: true, agentVisible: true },
  content: [
    {
      type: 'toolResponse',
      id: 'tool-1',
      toolResult: {
        status: 'success',
        value: { content: [{ type: 'resource', resource: FIGURE_RESOURCE }] },
      },
    },
  ],
} as unknown as Message;

const transcript: Message[] = [assistantWithFigureCall, figureToolResponse];

/** An application built, then launched: two calls, two cards, one application. */
const appTranscript: Message[] = ['build_app', 'launch_app'].flatMap((tool, n) => {
  const metadata = { userVisible: true, agentVisible: true };
  const resource = {
    uri: 'ui://agent-drafter/desk-planner',
    mimeType: 'text/html',
    blob: btoa(`<!doctype html><p>${tool}</p>`),
  };
  const row = (id: string, role: string, content: unknown) => ({
    id,
    role,
    created: 1_700_000_010 + n,
    metadata,
    content: [content],
  });
  return [
    row(`app-call-${n}`, 'assistant', {
      type: 'toolRequest',
      id: `app-${n}`,
      toolCall: { status: 'success', value: { name: `agent_drafter__${tool}`, arguments: {} } },
    }),
    row(`app-result-${n}`, 'user', {
      type: 'toolResponse',
      id: `app-${n}`,
      toolResult: {
        status: 'success',
        value: { content: [{ type: 'resource', resource }] },
      },
    }),
  ] as unknown as Message[];
});
function linkedFileTranscript(fromSessionId?: string): Message[] {
  return [
    {
      id: 'file-prior',
      role: 'assistant',
      created: 1_700_000_002,
      metadata: {
        userVisible: true,
        agentVisible: true,
        ...(fromSessionId
          ? { provenance: { kind: 'agent_injection' as const, fromSessionId } }
          : {}),
      },
      content: [{ type: 'text', text: 'Created `/tmp/project/results/report.md`.' }],
    },
    {
      id: 'file-current',
      role: 'assistant',
      created: 1_700_000_003,
      metadata: { userVisible: true, agentVisible: true },
      content: [{ type: 'text', text: '[Open report](report.md)' }],
    },
  ];
}

/**
 * The panel reads a file and prepares HTML through the main process. Stubbed
 * from ArtifactViewer.test.tsx, because the real `ArtifactViewer` is mounted
 * here on purpose — "the panel actually mounts on this surface" is the thing
 * under test, so mocking it away would delete the assertion.
 */
function installElectronMock() {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: {
      prepareArtifactHtml: vi.fn(async ({ html }: { html: string }) => ({ html })),
      readArtifactFile: vi.fn(async () => ({ kind: 'error', found: false, error: 'not used' })),
      openArtifactInBrowser: vi.fn(),
      openDirectoryInExplorer: vi.fn(),
      openExternal: vi.fn(),
      getSecretKey: vi.fn().mockResolvedValue('secret'),
      getBiorouterdHostPort: vi.fn().mockResolvedValue('http://localhost:8765'),
      broadcastThemeChange: vi.fn(),
      on: vi.fn().mockReturnValue(() => undefined),
    },
  });
}

function artifactPanel(): Element | null {
  return document.querySelector(`[${ARTIFACT_PANEL_ATTR}]`);
}

function sharedSession(
  messages: Message[] = transcript,
  shareToken = 'token-1'
): SharedSessionDetails {
  return {
    share_token: shareToken,
    created_at: 1_700_000_000,
    base_url: 'https://share.test',
    description: 'Cohort volcano plot',
    working_dir: '/tmp/project',
    messages,
    message_count: messages.length,
    total_tokens: null,
  };
}

function savedSession(over: Partial<Session> = {}): Session {
  return {
    id: '20260814_120000',
    name: 'Cohort volcano plot',
    created_at: '2026-08-14T12:00:00Z',
    updated_at: '2026-08-14T12:00:00Z',
    working_dir: '/tmp/project',
    message_count: transcript.length,
    extension_data: {},
    conversation: transcript,
    ...over,
  } as Session;
}

beforeEach(() => {
  vi.clearAllMocks();
  artifactChat.current = null;
  installElectronMock();
});

/** The figure, drawn in the answer: its one frame, once it has been made. */
async function figureInAnswer(): Promise<HTMLElement> {
  const block = document.querySelector<HTMLElement>('[data-inline-artifact]');
  expect(block).toHaveAttribute('data-inline-artifact', 'call:tool-1');
  await waitFor(() => expect(block?.querySelectorAll('iframe')).toHaveLength(1));
  return block as HTMLElement;
}

async function expectOnlyTheFigure() {
  const frame = (await figureInAnswer()).querySelector('iframe');
  expect(frame?.getAttribute('sandbox')).not.toContain('allow-same-origin');
  expect(document.querySelectorAll('iframe')).toHaveLength(1);
  expect(screen.queryByTestId('mcp-ui-frame')).not.toBeInTheDocument();
  // Nobody is there to answer.
  expect(screen.queryByRole('button', { name: 'Ask about it' })).not.toBeInTheDocument();
}

/** Nothing opens because a chat was opened; the figure opens because the reader asked for it. */
async function expectPanelOnlyWhenAsked() {
  await figureInAnswer();
  expect(artifactPanel()).toBeNull();

  fireEvent.click(screen.getByRole('button', { name: 'Open in the side panel' }));

  await waitFor(() => expect(artifactPanel()?.querySelectorAll('iframe')).toHaveLength(1));
  expect(screen.getByRole('tab', { name: /Chart Visualization/ })).toBeInTheDocument();
  expect(screen.queryByTestId('mcp-ui-frame')).not.toBeInTheDocument();
}

/** Every card of an application opens the one tab it has, under the key the chat knows it by. */
async function expectOneTabPerApp(key: PanelKey) {
  const cards = screen.getAllByRole('button', { name: /Desk Planner/ });
  expect(cards).toHaveLength(2);
  for (const card of cards) fireEvent.click(card);
  await waitFor(() => expect(artifactPanel()).not.toBeNull());
  expect(panelStore.get(key).tabs.map((tab) => tab.entries[tab.index].place)).toEqual([
    { kind: 'artifact', key: 'app:desk-planner' },
  ]);
}

/** The chat's index, by which a figure knows whether it is the current version, and no repair. */
function expectReadOnlyIndex() {
  expect(artifactChat.current?.index.get().ordered).toMatchObject([
    { callId: 'tool-1', title: 'Chart Visualization' },
  ]);
  expect(artifactChat.current?.onRenderError).toBeUndefined();
}

describe('a shared transcript', () => {
  function sharedView(messages: Message[] = transcript, shareToken = 'token-1') {
    return (
      <ThemeProvider>
        <MemoryRouter>
          <SharedSessionView
            session={sharedSession(messages, shareToken)}
            isLoading={false}
            error={null}
            onRetry={vi.fn()}
          />
        </MemoryRouter>
      </ThemeProvider>
    );
  }

  function renderShared(messages: Message[] = transcript, shareToken = 'token-1') {
    return render(sharedView(messages, shareToken));
  }

  it('draws a figure in the answer, with the one renderer there is', async () => {
    renderShared();
    await expectOnlyTheFigure();
  });

  it('gives its figures and its panel the chat’s index, and nothing to repair with', () => {
    renderShared();
    expectReadOnlyIndex();
  });

  it('opens nothing by itself, and the figure in the side panel when the reader asks', async () => {
    renderShared();
    await expectPanelOnlyWhenAsked();
  });

  it('opens one tab for an application, whichever of its cards is clicked', async () => {
    renderShared(appTranscript, 'token-app');
    await expectOneTabPerApp('view:shared:token-app');
  });

  it('resolves a basename link from earlier same-session file provenance', async () => {
    renderShared(linkedFileTranscript());
    fireEvent.click(await screen.findByRole('button', { name: 'Open report' }));
    await waitFor(() =>
      expect(window.electron.readArtifactFile).toHaveBeenCalledWith(
        '/tmp/project/results/report.md'
      )
    );
  });

  it('does not reuse foreign-origin file provenance', async () => {
    renderShared(linkedFileTranscript('foreign-session'));
    fireEvent.click(await screen.findByRole('button', { name: 'Open report' }));
    await waitFor(() =>
      expect(window.electron.readArtifactFile).toHaveBeenCalledWith('/tmp/project/report.md')
    );
  });

  it('isolates provenance when the same transcript is rerendered under another share token', async () => {
    const messages = linkedFileTranscript('shared:token-1');
    const { rerender } = renderShared(messages, 'token-1');
    fireEvent.click(await screen.findByRole('button', { name: 'Open report' }));
    await waitFor(() =>
      expect(window.electron.readArtifactFile).toHaveBeenCalledWith(
        '/tmp/project/results/report.md'
      )
    );

    fireEvent.click(screen.getByRole('button', { name: PREVIEW_COPY.closePanel }));
    await waitFor(() => expect(artifactPanel()).toBeNull());
    vi.mocked(window.electron.readArtifactFile).mockClear();
    rerender(sharedView(messages, 'token-2'));
    fireEvent.click(await screen.findByRole('button', { name: 'Open report' }));
    await waitFor(() =>
      expect(window.electron.readArtifactFile).toHaveBeenCalledWith('/tmp/project/report.md')
    );
  });
});

describe('a saved transcript', () => {
  function renderSaved(over: Partial<Session> = {}) {
    return render(
      <ThemeProvider>
        <MemoryRouter>
          <SessionHistoryView
            session={savedSession(over)}
            isLoading={false}
            error={null}
            onBack={vi.fn()}
            onRetry={vi.fn()}
            showActionButtons={false}
          />
        </MemoryRouter>
      </ThemeProvider>
    );
  }

  it('draws a figure in the answer, with the one renderer there is', async () => {
    renderSaved();
    await expectOnlyTheFigure();
  });

  it('gives its figures and its panel the chat’s index, and nothing to repair with', () => {
    renderSaved();
    expectReadOnlyIndex();
  });

  it('opens nothing by itself, and the figure in the side panel when the reader asks', async () => {
    renderSaved();
    await expectPanelOnlyWhenAsked();
  });

  it('opens one tab for an application, whichever of its cards is clicked', async () => {
    renderSaved({ id: 'saved-app', conversation: appTranscript });
    await expectOneTabPerApp('view:history:saved-app');
  });

  it('gives the transcript the real session id instead of a fabricated one', () => {
    const { container } = renderSaved();

    // The strong form: read the id the transcript was actually handed. An
    // id-shaped string that never reaches the DOM would be invisible to any
    // innerHTML check.
    expect(listSpy).toHaveBeenCalledWith(expect.objectContaining({ sessionId: '20260814_120000' }));
    expect(listSpy).not.toHaveBeenCalledWith(
      expect.objectContaining({ sessionId: 'session-preview' })
    );
    expect(container.innerHTML).not.toContain('session-preview');
  });

  it('resolves a basename link from earlier same-session file provenance', async () => {
    const messages = linkedFileTranscript('20260814_120000');
    renderSaved({ conversation: messages, message_count: messages.length });
    fireEvent.click(await screen.findByRole('button', { name: 'Open report' }));
    await waitFor(() =>
      expect(window.electron.readArtifactFile).toHaveBeenCalledWith(
        '/tmp/project/results/report.md'
      )
    );
  });
});
