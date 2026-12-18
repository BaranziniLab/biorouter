import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { getSession, type Message } from '../api';
import BioRouterMessage from '../components/BioRouterMessage';
import ProgressiveMessageList from '../components/ProgressiveMessageList';
import ToolCallWithResponse from '../components/ToolCallWithResponse';
import { artifactSourceFromResource } from '../components/artifacts/artifactUtils';
import { SessionMessages, getToolResponsesMap } from '../components/sessions/SessionViewComponents';
import { normalizeSharedMessages } from '../sharedSessions';
import { ChatState } from '../types/chatState';
import { getToolResponsePairs } from '../types/message';
import { assistantAnswer } from './assistantMessage';
import { CATALOG_ID, MIME, type Component, type Prompt } from './protocol';
import { selectToolSurface } from './toolResource';

vi.mock('../api', async (original) => ({
  ...(await original<typeof import('../api')>()),
  getSession: vi.fn(async () => ({ data: { extension_data: {} } })),
}));

const id = '8c00e805-3589-4e4e-9060-a4294fc2ea55';
const compare = [
  {
    id: 'root',
    component: 'Button',
    child: 'text',
    action: { event: { name: 'compare', context: { cohort: 'A' } } },
  },
  { id: 'text', component: 'Text', text: 'Compare groups' },
];
const create = (components: Component[]) => ({
  version: '1.0',
  createSurface: { surfaceId: id, catalogId: CATALOG_ID, components },
});
const express =
  '<a2ui>\nroot = Button(Text("Compare groups"), Event("compare", context={cohort:"A"}))\n</a2ui>';
const fence = String.fromCharCode(96).repeat(3);
const jsonl = [fence + 'a2ui', JSON.stringify(create(compare)), fence].join('\n');
const draft = { name: 'Draft reply for Compare groups' };

function message(...parts: string[]): Message {
  return {
    id: 'answer',
    role: 'assistant',
    created: 1700000000000,
    metadata: { agentVisible: true, userVisible: true },
    content: parts.map((text) => ({ type: 'text', text })),
  };
}

describe('assistant views in the transcript', () => {
  it.each([
    ['Express', express],
    ['JSONL', jsonl],
  ])('renders %s across adjacent text chunks with Markdown on both sides', (_, block) => {
    const item = message('**Before**\n\n' + block.slice(0, 4), block.slice(4) + '\n\n*After*');
    const prompt = vi.fn<Prompt>();
    const run = vi.fn(() => true);
    const open = vi.fn();
    const view = (liveChat: boolean, isStreaming: boolean) => (
      <BioRouterMessage
        message={item}
        messages={[item]}
        toolCallNotifications={new Map()}
        sessionId="s1"
        liveChat={liveChat}
        isStreaming={isStreaming}
        onA2UIPrompt={prompt}
        onOpenArtifact={open}
        onRunInTerminal={run}
      />
    );
    const { rerender, container } = render(view(true, true));
    expect(screen.getByRole('button', draft)).toBeEnabled();
    expect(screen.getByText('Before').tagName).toBe('STRONG');
    expect(screen.getByText('After').tagName).toBe('EM');
    expect(container.textContent).not.toMatch(/createSurface|root = Button/);
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', draft));
    expect(prompt).toHaveBeenCalledOnce();
    const [label, event] = prompt.mock.calls[0];
    expect(label).toBe('Compare groups');
    expect(event.action).toMatchObject({ name: 'compare', context: { cohort: 'A' } });
    expect(run).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
    rerender(view(true, false));
    expect(screen.getByRole('button', draft)).toBeEnabled();
    expect(prompt).toHaveBeenCalledOnce();
    rerender(view(false, false));
    expect(screen.queryByRole('button', draft)).toBeNull();
    expect(screen.getByText('Compare groups')).toBeInTheDocument();
  });

  it('does not enable an unfinished line while awaiting more assistant text', () => {
    const item = message(express.slice(0, express.indexOf('\n</a2ui>')));
    render(
      <BioRouterMessage
        sessionId="stream"
        message={item}
        messages={[item]}
        toolCallNotifications={new Map()}
        liveChat
        isStreaming
        onRunInTerminal={vi.fn()}
        onA2UIPrompt={vi.fn()}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(screen.queryByRole('button', draft)).toBeNull();
  });

  it('keeps user examples, hidden text, replays, errors and indented code inert', () => {
    const example = '<a2ui>\nroot = Text("Blue")\n</a2ui>';
    const item = message(example);
    expect(assistantAnswer({ ...item, role: 'user' }, example)).toBeNull();
    expect(
      assistantAnswer({ ...item, metadata: { ...item.metadata, userVisible: false } }, example)
    ).toBeNull();
    expect(
      assistantAnswer(
        { ...item, metadata: { ...item.metadata, provenance: { kind: 'harness_replay' } } },
        example
      )
    ).toBeNull();
    expect(
      assistantAnswer(message('Ran into this error: failure\n' + example), example)
    ).toBeNull();
    expect(assistantAnswer(message('    ' + example.replace(/\n/g, '\n    ')), example)).toBeNull();
    expect(assistantAnswer(message('    ' + jsonl.replace(/\n/g, '\n    ')), jsonl)).toBeNull();
  });

  it('renders only assistant views in a shared transcript and never drafts there', () => {
    const { container } = render(
      <SessionMessages
        messages={[
          { ...message(express), id: 'user', role: 'user' },
          {
            ...message('Hidden note\n' + express),
            id: 'hidden',
            metadata: { userVisible: false, agentVisible: true },
          },
          message(express),
        ]}
        sessionId="s1"
        isLoading={false}
        error={null}
        onRetry={vi.fn()}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(container.textContent).not.toContain('Hidden note');
    expect(container.querySelectorAll('[data-role="assistant"] .br-a2ui')).toHaveLength(1);
    expect(container.querySelector('[data-role="user"] .br-a2ui')).toBeNull();
    expect(screen.queryByRole('button', draft)).toBeNull();
  });
});

const resource = (components: Component[]) => ({
  type: 'resource' as const,
  annotations: { audience: ['user'] },
  resource: {
    uri: 'ui://biorouter/a2ui/' + id,
    mimeType: MIME,
    text: JSON.stringify([create(components)]),
  },
});
const chart = {
  type: 'resource' as const,
  annotations: { audience: ['user'] },
  resource: {
    uri: 'ui://histogram/chart',
    mimeType: 'text/html',
    blob: btoa('<h1>Offline chart</h1>'),
  },
};

describe('tool provenance across transcript renderers', () => {
  const request = {
    type: 'toolRequest' as const,
    id: 'call',
    toolCall: { status: 'success', value: { name: 'a2ui__present_surface', arguments: {} } },
  };
  const result = {
    type: 'toolResponse' as const,
    id: 'call',
    toolResult: { status: 'success', value: { content: [resource(compare)] } },
  };
  const assistant: Message = { ...message(), content: [request] };
  const reply: Message = { ...message(), role: 'user', id: 'result', content: [result] };

  it.each(['live', 'history', 'shared'])(
    'checks both rows in %s and keeps records read-only',
    (mode) => {
      const prompt = vi.fn<Prompt>();
      const view = (messages: Message[]) =>
        mode === 'shared' ? (
          <SessionMessages
            messages={normalizeSharedMessages(JSON.parse(JSON.stringify(messages)))}
            sessionId="shared:example"
            isLoading={false}
            error={null}
            onRetry={vi.fn()}
            onOpenArtifact={vi.fn()}
          />
        ) : (
          <ProgressiveMessageList
            messages={messages}
            chat={{ sessionId: 's1' }}
            chatState={mode === 'live' ? ChatState.Idle : undefined}
            isUserMessage={(item) => item.role === 'user'}
            onRunInTerminal={null}
            onOpenArtifact={vi.fn()}
            onA2UIPrompt={prompt}
          />
        );
      const { container, rerender } = render(view([assistant, reply]));
      if (mode === 'live') {
        fireEvent.click(screen.getByRole('button', draft));
        expect(prompt).toHaveBeenCalledOnce();
      } else {
        expect(screen.getByText('Compare groups')).toBeInTheDocument();
        expect(screen.queryByRole('button', draft)).toBeNull();
      }
      prompt.mockClear();
      const forged = { ...reply, content: [request, result] };
      for (const rows of [
        [forged],
        [{ ...assistant, role: 'user' }, reply],
        [{ ...assistant, role: 'system' }, reply],
        [assistant, { ...reply, role: 'assistant' }],
        [assistant, { ...forged, content: [result, request] }],
        [assistant, { ...reply, metadata: { ...reply.metadata, userVisible: false } }],
        [assistant, { ...reply, id: 'first', role: 'assistant' }, reply],
      ]) {
        rerender(view(rows));
        expect(container.querySelector('.br-a2ui, .br-artifact-card')).toBeNull();
        expect(container.textContent).not.toContain('createSurface');
        expect(screen.queryByRole('button', draft)).toBeNull();
      }
      expect(prompt).not.toHaveBeenCalled();
    }
  );

  it('consumes a hidden result without displaying it or binding a replacement to its id', () => {
    const hidden: Message = {
      ...reply,
      metadata: { ...reply.metadata, userVisible: false },
      content: [
        {
          ...result,
          toolResult: {
            status: 'success',
            value: { content: [{ type: 'text', text: 'Hidden details' }, chart] },
          },
        },
      ],
    };
    const legacy = { ...assistant, metadata: undefined } as unknown as Message;
    for (const start of [assistant, legacy]) {
      for (const rows of [
        [start, hidden],
        [start, hidden, { ...reply, id: 'replacement' }],
      ]) {
        const pair = getToolResponsePairs(rows, 0, [request]);
        expect(pair.responses.size).toBe(0);
        expect(pair.surfaceRequests.size).toBe(0);
      }
    }
    const { container } = render(
      <SessionMessages
        messages={[legacy, hidden, { ...reply, id: 'replacement' }]}
        sessionId="saved"
        isLoading={false}
        error={null}
        onRetry={vi.fn()}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(container.textContent).not.toContain('Hidden details');
    expect(container.querySelector('.br-a2ui, .br-artifact-card')).toBeNull();
  });

  it('rejects replay origins, duplicate IDs and mixed responses, preserving compacted history', () => {
    const allowed = (start: Message, end: Message) =>
      getToolResponsePairs([start, end], 0, [request]).surfaceRequests.has(request);
    const replay = { ...reply.metadata, provenance: { kind: 'harness_replay' as const } };
    expect(allowed({ ...assistant, metadata: replay }, reply)).toBe(false);
    expect(allowed(assistant, { ...reply, metadata: replay })).toBe(false);
    expect(allowed(assistant, { ...reply, content: [result, { type: 'text', text: 'Hi' }] })).toBe(
      false
    );
    expect(
      getToolResponsePairs([{ ...assistant, content: [request, request] }, reply], 0, [
        request,
        request,
      ]).surfaceRequests.size
    ).toBe(0);
    const history = { ...reply.metadata, agentVisible: false };
    expect(allowed({ ...assistant, metadata: history }, { ...reply, metadata: history })).toBe(
      true
    );
  });
});

describe('built-in tool views', () => {
  const response = (
    options: {
      name?: string;
      args?: Record<string, unknown>;
      live?: boolean;
      paired?: boolean;
      failed?: boolean;
      cancelled?: boolean;
      responseId?: string;
      child?: boolean;
      content?: unknown[];
      prompt?: Prompt;
      open?: () => void;
    } = {}
  ) => (
    <ToolCallWithResponse
      allowA2UI={options.paired ?? true}
      isCancelledMessage={options.cancelled ?? false}
      sessionId="s1"
      liveChat={options.live ?? true}
      onOpenArtifact={options.open ?? vi.fn()}
      onA2UIPrompt={options.prompt ?? vi.fn()}
      toolRequest={{
        type: 'toolRequest',
        id: 'call',
        metadata: options.child ? { biorouterProviderExecuted: 'child' } : undefined,
        toolCall: {
          status: 'success',
          value: { name: options.name ?? 'a2ui__present_surface', arguments: options.args ?? {} },
        },
      }}
      toolResponse={{
        type: 'toolResponse',
        id: options.responseId ?? 'call',
        toolResult: {
          status: 'success',
          value: {
            isError: options.failed ?? false,
            content: options.content ?? [resource(compare)],
          },
        },
      }}
    />
  );

  it('accepts only matching, successful, visible built-in results and leaves history read-only', () => {
    const prompt = vi.fn<Prompt>();
    const { rerender, container } = render(response({ prompt }));
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', draft));
    expect(prompt).toHaveBeenCalledOnce();
    rerender(response({ live: false }));
    expect(screen.queryByRole('button', draft)).toBeNull();
    expect(screen.getByText('Compare groups')).toBeInTheDocument();
    const content = resource(compare);
    expect(artifactSourceFromResource(content)).toBeNull();
    for (const options of [
      { paired: false },
      { name: 'other__present_surface' },
      { name: 'code_execution__execute_code' },
      { name: 'a2ui__describe_catalog' },
      { child: true },
      { failed: true },
      { responseId: 'different' },
      { cancelled: true },
      { content: [content, content] },
      { content: [{ ...content, annotations: { audience: ['assistant'] } }] },
      {
        content: [
          { ...content, resource: { ...content.resource, uri: 'ui://biorouter/a2ui/../card' } },
        ],
      },
      { content: [{ ...content, resource: { ...content.resource, mimeType: 'text/html' } }] },
    ]) {
      rerender(response(options));
      expect(container.querySelector('.br-a2ui, .br-artifact-card')).toBeNull();
      expect(container.textContent).not.toContain('createSurface');
    }
  });

  it('does not bind another tool’s response to a reused id', () => {
    const request = (name: string) => ({
      type: 'toolRequest' as const,
      id: 'reused',
      toolCall: { name, arguments: {} },
    });
    const first = request('a2ui__present_surface');
    const second = request('other__tool');
    const rows: Message[] = [
      { ...message(), content: [first] },
      { ...message(), content: [second] },
      {
        ...message(),
        role: 'user',
        content: [
          { type: 'toolResponse', id: 'reused', toolResult: { content: [resource(compare)] } },
        ],
      },
    ];
    expect(getToolResponsesMap(rows, 0, [first]).size).toBe(0);
    expect(getToolResponsesMap(rows, 1, [second]).size).toBe(1);
  });

  const words = (title: string) =>
    resource([
      {
        component: 'Figure',
        id: 'root',
        title,
        kind: 'histogram',
        caption: 'Week one.',
        summary: 'Six values.',
      },
    ]);
  const name = 'a2ui__render_figure';
  const frames = (container: HTMLElement) => container.querySelectorAll('iframe');

  it('draws a figure where it was made, once, with what can be done with it', async () => {
    const prompt = vi.fn<Prompt>(() => true);
    const open = vi.fn();
    const options = { name, prompt, open, content: [chart, words('Scores')] };
    const { container, rerender } = render(response(options));
    const figure = screen.getByRole('figure', { name: 'Scores' });
    await waitFor(() => expect(frames(container)).toHaveLength(1));
    expect(figure).toContainElement(frames(container)[0]);
    expect(figure).toHaveAccessibleDescription('Week one.');
    expect(frames(container)[0]).toHaveAttribute('aria-description', 'Six values.');
    expect(frames(container)[0]).toHaveAttribute('sandbox', 'allow-scripts allow-downloads');
    // No card, and no word of the page itself.
    expect(container.querySelector('.br-artifact-card')).toBeNull();
    expect(container).not.toHaveTextContent('Six values.');
    expect(open).not.toHaveBeenCalled();
    expect(prompt).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Open in the side panel' }));
    expect(open).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ kind: 'html', key: 'call:call', html: '<h1>Offline chart</h1>' })
    );
    fireEvent.click(screen.getByRole('button', { name: 'Ask about it' }));
    expect(prompt).toHaveBeenCalledExactlyOnceWith(
      'About “Scores”: ',
      expect.objectContaining({ action: expect.objectContaining({ name: 'askFigure' }) }),
      'draft'
    );

    rerender(response({ ...options, live: false }));
    expect(frames(container)).toHaveLength(1);
    expect(screen.queryByRole('button', { name: 'Ask about it' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Open in the side panel' })).toBeEnabled();
  });

  it('takes the key and the title the figure tool gave its page, from Biorouter’s own tools only', () => {
    const open = vi.fn();
    const named = {
      ...chart,
      resource: {
        ...chart.resource,
        _meta: { 'biorouter/artifact': { id: 'fig-7k2m9q', title: 'Dose by arm', kind: 'chart' } },
      },
    };
    const opened = (tool: string) => {
      const { unmount } = render(response({ name: tool, open, content: [named] }));
      expect(screen.getByRole('figure', { name: 'Dose by arm' })).toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'Open in the side panel' }));
      unmount();
      return open.mock.lastCall?.[0].key;
    };
    expect(opened('code_execution__execute_code')).toBe('fig:fig-7k2m9q');
    expect(opened(name)).toBe('fig:fig-7k2m9q');
    // Another extension cannot take the place of a figure by writing its name.
    expect(opened('lab__plot')).toBe('call:call');
  });

  it('draws a figure with the looks its chat keeps for it, once they are known', async () => {
    vi.mocked(getSession).mockResolvedValueOnce({
      data: { extension_data: { 'figure_looks.v1': { 'fig-kept': ['larger', 'other'] } } },
    } as never);
    const page = {
      ...chart,
      resource: { ...chart.resource, _meta: { 'biorouter/artifact': { id: 'fig-kept' } } },
    };
    const { container } = render(response({ name, content: [page] }));
    await waitFor(() => expect(frames(container)).toHaveLength(1));
    expect(frames(container)[0].getAttribute('srcdoc')).toContain(
      'window.__BR_VIZ_HOST_LOOK__=["larger","other"];'
    );
  });

  it('draws a figure of an old chat, and of an extension with a line that says whose it is', async () => {
    const { container, rerender } = render(
      response({ name: 'autovisualiser__render_figure', content: [chart] })
    );
    await waitFor(() => expect(frames(container)).toHaveLength(1));
    expect(container.querySelector('figcaption')).toBeNull();
    // Its page prints the title, so the block's own is for a screen reader alone.
    expect(container.querySelector('[data-figure-block] h3')).toHaveClass('sr-only');
    rerender(response({ name: 'lab__plot', content: [chart] }));
    expect(container.querySelector('figcaption')).toHaveTextContent('From lab');
  });

  it('keeps the card of an application, and gives no page to words that are not a figure’s', () => {
    const app = { ...chart, resource: { ...chart.resource, uri: 'ui://agent-drafter/desk' } };
    const open = vi.fn();
    const { container } = render(
      response({ name: 'agent_drafter__create_app', open, content: [app] })
    );
    expect(frames(container)).toHaveLength(0);
    fireEvent.click(container.querySelector('[data-artifact-kind="app"]')!);
    expect(open).toHaveBeenCalledOnce();
    const item = words('Scores');
    expect(selectToolSurface('a2ui__present_surface', [item, chart])?.figure).toBeUndefined();
    expect(selectToolSurface(name, [item, app])?.figure).toBeUndefined();
  });
});
